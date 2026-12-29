# Backmux v2 Maiden-Voyage Plan

The web application is reframed as the **Backmux Web UI**, where **Backmux Todo** is one workspace section alongside recording search, xterm/`term.js` terminal panes, web Chat over A2A, unified browser voice, and permission-gated computer use.

All v2 roadmap tickets (`#26`–`#34`) are staged in **`Backlog`** with the supervisor **inactive** until approved.

## Branch & Execution Strategy

- **Branch isolation:** Once approved, create a dedicated worktree off `dev` on `feature/v2-maiden-voyage` (leaving the main checkout clean on `dev`).
- **Two-tier approval:**
  - **Upfront (human approves once):** This architecture plan, phase order, and the **Feature-Retention Checklist** below.
  - **Autonomous lane:** Phase 0 defects (`#17`–`#25`) and subtasks under an approved phase flow `Todo → In Progress → Agent Review → Merging → Done`, implemented by fast coding workers and verified against diffs, tests, and retention criteria by a separate reasoning reviewer model.
  - **Escalation:** Pause at `Human Review` only for architectural changes, epic sign-off, or flagged feature-retention risks.

## Phase Order & Ticket Map

```mermaid
flowchart LR
  P0["Phase 0: Defects (#17-#25)"] --> P1["Phase 1 (#26): TUI Web & ACME Menu"]
  P1 --> P2["Phase 2 (#27): Native Runner & Peer Review"]
  P2 --> P3["Phase 3 (#28): Binary Slim-Down"]
  P3 --> P4["Phase 4 (#29): Native '/' Launcher, MCP & A2A"]
  P4 --> P5["Phase 5 (#30): Rust PTY Holder & Format 6 WSS"]
  P5 --> P6["Phase 6 (#31): .backmux/ Search & Provenance Vault"]
  P6 --> P7["Phase 7 (#32): Native OS WebView Shell"]
  P4 --> P8["Phase 8 (#33): Unified Browser Voice"]
  P4 --> P9["Phase 9 (#34): Unified Computer Use"]
```

### Phase 0 — Review Findings & Stability Baseline (`Todo` `#17`–`#25`)

| ID | Priority | Summary |
| --- | --- | --- |
| `#17` | high | Fix undeclared `TH_REC_COLOR_RGB` breaking `cargo test -p libth` (`ffi_rec.c:137`) |
| `#18` | high | Fix `Escape` coalescing with text/SGR mouse in a single PTY read (`mux_input.c:218-235`) |
| `#19` | high | Unify `XDG_STATE_HOME` store resolution between C runtime (`layout.c:31`) and Rust (`providers.rs:20-27`) |
| `#20` | normal | Pipe recording merges interleaved stdout and stderr in `.th6` (`test_docker.sh:97`) |
| `#21` | normal | Sync `todo.txt` purpose line with `index.txt` (`test_help.sh:196`) |
| `#22` | low | Remove verbatim duplicated block in `src/cli/help/commands/config.txt:57-105` |
| `#23` | normal | Fix `cppcheck` CI exit-1 false positives and pre-existing `backmux` clippy errors |
| `#24` | normal | Bound default `TEST_JOBS` in `tests/lib_runner.sh:133` against `fs.inotify.max_user_instances` |
| `#25` | low | Fix `/proc/self/task` race in `oauth::tunnel::tests` (`tunnel_tests.rs:68-73`) |

*(Also reconcile existing `proposed` issues `#1`–`#16` as they touch Phases 5–6.)*

### Phases 1–9 — Maiden-Voyage Roadmap (`Backlog` `#26`–`#34`)

| Phase | Ticket | Priority | Blocked By | Core Deliverable |
| --- | --- | --- | --- | --- |
| **1** | `#26` | high | `#19` | **TUI Web & ACME menu + cross-OS auto-browser login:** start/stop `backmux web`, pick `--http-only` vs `:80/:443` vs reverse proxy, set domains/public IP, view cert expiry/ARI & trigger renewal, view live project/ticket status, and launch the authenticated browser via `open_url` (`--open`, TUI button, `web.open` MCP concierge action) using a single-use fragment exchange code swapped for an `HttpOnly; SameSite=Strict` cookie and scrubbed from the URL. |
| **2** | `#27` | high | `#26` | **Decouple Todo from ACP:** native CLI pane runner (ACP optional), neutralize `"## Codex Workpad"`, multi-harness pool (strong coding workers vs reasoning reviewers), quota/usage & plan-remaining balancing, autonomous `Agent Review` lane, post-review performance telemetry. |
| **3** | `#28` | normal | `#27` | **Binary slim-down:** standardize TLS on `ring` (drop `aws-lc-rs`/`aws-lc-sys`), consolidate 3 HTTP stacks onto 1 (drop `ureq`), align duplicate crate versions, shed dead bloat. |
| **4** | `#29` | high | `#28` | **Native `/` launcher, concierge agents, web Chat, auto-MCP & A2A:** repurpose `Ctrl-Space /` into registry-backed native agent launcher (local/remote panes), trim the 35K-line universal `interface` UI, auto-inject Backmux MCP into native CLIs + Streamable HTTP MCP on `backmux web`, let user-facing agents act as mux concierges (including `web.open`), and move Chat into the browser over structured A2A unifying multi-machine agents into one web pane. |
| **5** | `#30` | high | `#29` (rel `#17`) | **Unified Rust PTY holder + Format 6 two-way WSS:** replace split C brokers and 6.2 MB `backmux-shim` with one compact Rust holder; SSH bootstraps `(session_id, unique_key)`, remote caches `.th6` recordings locally on disconnect, reconnects directly over authenticated WSS carrying screen deltas + keyboard/mouse/resize. |
| **6** | `#31` | normal | `#30` | **`.backmux/` console search, fixed-size panes & provenance Vault:** SQLite FTS5 index across `.th6` recordings + peer contact/resume, fixed logical pane size with cursor-following & dynamic web font scaling, launch-provenance Vault gating (anti-spoofing) with on-the-fly `.env` uncovering for tests while keeping console redaction intact. |
| **7** | `#32` | low | `#31` | **Native OS WebView desktop shell (later goal):** mount the Backmux Web UI inside thin OS-provided WebViews (WebView2 / WKWebView / WebKitGTK, no Electron/Chromium bloat) with native window controls and single-use local auth handoff. |
| **8** | `#33` | normal | `#29` | **Unified browser voice interface:** host-OS browser mic capture + Whisper STT and responsive streaming TTS across Chat, commands, and A2A—eliminating choppy WSL↔Windows audio bridging. |
| **9** | `#34` | normal | `#29` | **Unified permission-gated computer use:** extend Backmux's `screenshot`/`send`/`mouse` control into a unified MCP computer-use layer for capable models (Linux/macOS + Windows interop bridge for testing Windows apps) with policy gates, instant abort kill-switch, and audit recording. |

## Multi-Agent Role Split & Voice Recommendation

- **Orchestrator / Planner (high-reasoning):** maintains epic plan, decomposes approved phases into `Todo` tickets, checks retention criteria, escalates contract/scope changes.
- **Implementation Workers (fast strong coders):** implement isolated tickets on branches, keep diffs tight, run targeted verification, shed bloat during C → Rust migration.
- **Peer Reviewer (separate reasoning model):** reviews diffs, verifies Feature-Retention Checklist, runs regressions, moves passing tickets to `Merging` (or `Rework`).
- **TTS Engine (`#33`):** standardize on one streaming `TtsProvider` trait with instant barge-in/abort; default to **Kokoro-82M** (Apache 2.0) locally (**Piper** GPL-3.0 sidecar for ultra-fast weak CPU, **KittenTTS** int8 ONNX for in-browser), with Vault-backed opt-in for **Cartesia Sonic** (`<90 ms`) or **ElevenLabs Flash/Turbo** (`~100–150 ms`). Optional **Google Gemini TTS** / **Amazon Polly**.

## Binary Size & C → Rust Checkpoints

| Artifact / Metric | Baseline (`dev`) | Target Direction |
| --- | --- | --- |
| `./backmux` (static) | `39 MB` | `< 15 MB` after Phases 3–5 |
| `./backmux-dynamic` | `38 MB` | `< 14 MB` after Phases 3–5 |
| `./backmux-shim` (`remote_embed.o`) | `6.2 MB` (`3.1 MB`) | Replace with single compact Rust PTY holder |
| Duplicate TLS/crypto | `aws-lc-sys` (~3 MB+ `.o`) + `ring` | `ring` only (`cargo tree -i aws-lc-sys` empty) |
| HTTP stacks | `ureq` + `reqwest` + `hyper`/`axum` | Single outbound stack + `axum`/`hyper` server |
| `crates/backmux/src/ui` | `35,643` lines | Trim to launcher picker + shared primitives |
| C core (`console` + `runtime`) | `37,517 + 24,943` lines | Incrementally port holder/broker/runtime to Rust |

## Feature-Retention Checklist (Non-Negotiable)

- [ ] **Full terminal-mux workspace:** 9×9 map, zones, windows, A/B/C/D subquads, `[|]`/`[-]` axis toggle, zoom (`z`/`Z`), equal/custom splits, saved layouts.
- [ ] **Format 6 (`.th6`) recording & replay:** capture across resizes, rewind/playback, progressive search + similarity exclusion + region search, exact reconstruction, HTML & CRT export.
- [ ] **Remote recording cache & reconnect:** remote nodes cache `.th6` locally while disconnected and stream/flush back cleanly upon key-authenticated reconnect.
- [ ] **Remote OAuth relay:** host browser opening and loopback OAuth callback forwarding stay intact.
- [ ] **Centered Braille SVG watermarks & weather/effects:** logos stay centered/scaled behind text; weather/effects work and toggle cleanly.
- [ ] **Vault & console redaction:** zero secret leaks across stdout/stderr logs, screenshots, `.th6` recordings, API, and web responses.
- [ ] **Backmux Web UI + floating Todo mux window:** zero-polling `DirWatcher` live updates, auth cookies, `Origin` check, viewer read-only enforcement, `Ctrl-Space o` floating window.
- [ ] **Events, not polling:** OS-event waits (`pidfd`, `inotify`/`kqueue`, socket readiness, bus messages) with zero sleep-retry polling loops.
- [ ] **ACME TLS edge & reverse-proxy modes:** RFC 8738 `shortlived` IP + standard FQDN issuance/renewal, unknown SNI rejection, `--http-only`, `--proxy-protocol` v1/v2.
- [ ] **Repository guardrails:** `make lint` (600-line ceiling + layer direction), `-Werror` C builds, zero new clippy warnings, atomic install verification.

## Mac Studio M3 Migration Steps

Git does **not** transfer the local Backmux Todo SQLite database because `crates/backmux/src/project.rs` keys each checkout's scope hash to its local `.git` inode, creation time, and path.

1. Clone and check out the branch on the Mac Studio:
   ```sh
   git clone https://github.com/RchGrav/backmux.git
   cd backmux && git checkout feature/web-ui-v2-plan
   make backmux && make install PREFIX="$HOME/.local"
   ```
2. Print the Mac checkout's local scope hash:
   ```sh
   backmux api project.current
   ```
3. Copy the staged backup (`backmux-todo-migration.sqlite`, containing `#1`–`#34`) from the Linux/WSL host into `~/.local/state/backmux/tasks/<mac_scope>.sqlite`:
   ```sh
   install -d -m 700 ~/.local/state/backmux/tasks
   scp <user>@<wsl-host>:~/.local/state/backmux/backmux-todo-migration.sqlite \
     ~/.local/state/backmux/tasks/<mac_scope>.sqlite
   chmod 600 ~/.local/state/backmux/tasks/<mac_scope>.sqlite
   backmux todo list --state all
   ```
4. Optionally copy `~/.config/backmux/config` and recreate/transfer `~/.local/state/backmux/vault` as needed.
