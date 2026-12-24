# Deep Research Prompt: Exact Full-Log Extraction, TUI Toggle Keystrokes & JSON Schema for All 47 AI Coding Harnesses

Copy everything below the divider line into Deep Research:

---

You are conducting exhaustive, source-code-level systems research on **all 47 AI coding agent CLI harnesses** (all 46 entries published in `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json` v1.0.0, plus `aider`).

**Context:** Our terminal multiplexer and Python orchestrator (**Backmux + Monty**) uses the ACP registry **strictly as a package, discovery, and SVG icon feed**—we do **not** wrap harnesses in ACP at runtime. We run each harness's **full native CLI/TUI**, compress its live trajectory continuously into append-only Zstd (`.traj.zst`), and **intercept the user's verbose/full-log toggle keystroke (e.g., `Ctrl-O`)** so pressing it jumps straight into Backmux's searchable, filtered full-log viewer instead of flooding the PTY with megabytes of raw ANSI.

Do **not** skip, group, or summarize away smaller harnesses ("and 30 others..."). Inspect each project's official GitHub repo source code, npm/PyPI package contents, CLI `--help`, and documentation, and return **exact verified facts for every single one of the 47 harnesses**. Cite exact primary-source URLs/repo paths + dates and tag every material claim using Backmux's 4-tier evidence standard: **`[Verified]`**, **`[Inferred]`**, **`[Unverified]`**, or **`[Unverified — source unavailable]`**. Only mark a field `"unknown"` when a harness is closed-source and public docs/binary metadata genuinely do not specify it.

---

### Target Roster (All 47 Harnesses)

1. `amp-acp` — Amp (`amp` CLI; `https://github.com/tao12345666333/amp-acp` & Sourcegraph Amp CLI)
2. `antigravity-acp` — Google Antigravity (`antigravity` / `agy`)
3. `auggie` — Augment Code Auggie CLI (`@augmentcode/auggie`; `https://github.com/augmentcode/auggie`)
4. `autohand` — Autohand Code (`https://github.com/autohandai/code-cli`)
5. `bob` — IBM Bob (`@ibm/bob`)
6. `claude-acp` — Claude Code (`@anthropic-ai/claude-code` / native `claude` binary)
7. `cline` — Cline CLI (`cline`; `https://github.com/cline/cline`)
8. `codebuddy-code` — Tencent Codebuddy Code (`@tencent-ai/codebuddy-code`)
9. `codex-acp` — OpenAI Codex CLI (`@openai/codex` / Rust `codex` binary; `https://github.com/openai/codex`)
10. `cortex-code` — Snowflake Cortex Code (`cortex`)
11. `corust-agent` — Corust Agent (`https://github.com/Corust-ai/corust-agent-release`)
12. `crow-cli` — crow-cli (`https://github.com/crow-cli/crow-cli`)
13. `cursor` — Cursor CLI / Agent (`cursor-agent` / `cursor`)
14. `deepagents` — LangChain DeepAgents (`deepagents`; `https://github.com/langchain-ai/deepagentsjs`)
15. `devin` — Cognition Devin CLI (`https://github.com/CognitionAI/devin-cli`)
16. `dimcode` — DimCode (`dimcode`)
17. `dirac` — Dirac (`dirac-cli`; `https://github.com/dirac-run/dirac`)
18. `factory-droid` — Factory Droid (`droid`)
19. `fast-agent` — fast-agent (`https://github.com/evalstate/fast-agent`)
20. `gemini` — Google Gemini CLI (`@google/gemini-cli`; `https://github.com/google-gemini/gemini-cli`)
21. `github-copilot-cli` — GitHub Copilot CLI (`@github/copilot`; `https://github.com/github/copilot-cli`)
22. `gitlab-duo` — GitLab Duo (`https://gitlab.com/gitlab-org/editor-extensions/gitlab-lsp`)
23. `glm-acp-agent` — GLM Agent (`glm-acp-agent`; `https://github.com/stefandevo/glm-acp-agent`)
24. `goose` — Block Goose (`https://github.com/block/goose`)
25. `grok-build` — xAI Grok Build (`@xai-official/grok`)
26. `harn` — Burin Labs Harn (`https://github.com/burin-labs/harn`)
27. `junie` — JetBrains Junie (`https://github.com/JetBrains/junie-acp-release`)
28. `kilo` — Kilo Code CLI (`@kilocode/cli`; `https://github.com/Kilo-Org/kilocode`)
29. `kimchi` — Kimchi (`https://github.com/getkimchi/kimchi`)
30. `kimi` — Moonshot Kimi CLI (`https://github.com/MoonshotAI/kimi-cli`)
31. `kimi-code` — Moonshot Kimi Code (`@moonshot-ai/kimi-code`)
32. `kiro` — AWS Kiro CLI (`kiro-cli`; `https://github.com/kirodotdev/Kiro`)
33. `minimax-code` — MiniMax Code (`@minimax-ai/code-acp`)
34. `minion-code` — Minion Code (`https://github.com/femto/minion-code`)
35. `mistral-vibe` — Mistral Vibe (`vibe`; `https://github.com/mistralai/mistral-vibe`)
36. `muse-code` — Muse Code (`muse`)
37. `nova` — Compass Nova (`@compass-ai/nova`; `https://github.com/Compass-Agentic-Platform/nova`)
38. `opencode` — OpenCode (`https://github.com/anomalyco/opencode`)
39. `opencode-v2` — OpenCode legacy alias (document exact differences vs. `opencode`, if any)
40. `pi-acp` — pi coding agent (`@mariozechner/pi-coding-agent`)
41. `poolside` — Poolside (`https://github.com/poolsideai/pool`)
42. `qoder` — Qoder CLI (`@qoder-ai/qodercli`)
43. `qwen-code` — Alibaba Qwen Code (`@qwen-code/qwen-code`; `https://github.com/QwenLM/qwen-code`)
44. `sigit` — siGit Code (`@smbcloud/sigit`; `https://github.com/getsigit/sigit`)
45. `stakpak` — Stakpak (`https://github.com/stakpak/agent`)
46. `vtcode` — VT Code (`https://github.com/vinhnx/VTCode`)
47. `aider` — Aider (`aider-chat`; `https://github.com/Aider-AI/aider`)

---

### What to Research for EVERY Harness (Exact Source-Verified Answers)

#### 1. Exact Interactive TUI Keystroke(s) & Commands for Full Logs / Expanded Output
- **Primary toggle keystroke:** What exact keystroke toggles expanded tool outputs, thinking/reasoning blocks, verbose transcript, or full logs in the interactive TUI (e.g., `Ctrl-O`, `Ctrl-T`, `Ctrl-R`, `Ctrl-E`, `Alt-O`, `Tab`, `Enter`, etc.)? Give the **exact raw terminal byte(s) / CSI escape sequence** (e.g., `Ctrl-O` = `0x0f`).
- **Alternate toggles / slash commands:** List separate bindings/commands for expanding thinking, expanding tool stdout/diffs, opening debug logs, or exporting transcripts (e.g., `/export`, `/logs`, `/debug`, `/history`, `/transcript`, `/verbose`).
- **Screen-switching behavior on toggle:** Does pressing the toggle:
  - issue `CSI 2 J + CSI 3 J` (`ED 2 + ED 3`) and repaint the **primary screen** (like `agy` / BubbleTea inline),
  - enter **`?1049h` alternate screen** (full-screen modal/pager),
  - **fold/unfold rows inline** in place, or
  - spawn an **external pager** (`$PAGER` / `less`)?
- **Input widget geometry & sync:** Minimum height of the bottom prompt/chatbox (in rows), whether it grows dynamically as input wraps, and whether the TUI uses DEC Mode 2026 (`\x1b[?2026h..l`).

#### 2. Exact Ways to Get Full Unredacted Logs Out of the Harness (Live On-Disk + Flags/Env Vars)
- **Live on-disk session/transcript path globs:** Exact paths on **Linux**, **macOS**, and **WSL** (including any XDG env vars like `$XDG_DATA_HOME`, `$XDG_STATE_HOME`, `$CODEX_HOME`, `$CLAUDE_CONFIG_DIR`). Note whether a session writes separate **compact** vs. **full** transcripts (e.g., `transcript.jsonl` vs. `transcript_full.jsonl`).
- **Live incremental flush behavior:** Is the log flushed line-by-line / step-by-step while the interactive TUI is open so Backmux can watch its parent directory via `inotify` / `EVFILT_VNODE` and tail it live into `.traj.zst` with zero polling? Or is it buffered until exit / written to SQLite WAL?
- **Unlock flags & environment variables:** Exact CLI flags (`--log-file`, `--debug`, `--verbose`, `--save-trajectory`, `--session-log`, `--trace`, etc.) and env vars (`*_LOG`, `*_DEBUG`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_LOGS_EXPORTER`, etc.) that enable full unredacted tool inputs, stdout/stderr, thinking blocks, and API payloads.

#### 3. Exact Log & Event Format / Schema
- **Storage/stream format:** `JSONL` / `NDJSON`, `SQLite` (give exact table names & column DDL for sessions/messages/tool_calls/parts!), `JSON-RPC 2.0`, `SSE`, `Markdown`, `OTLP`, or plain text.
- **Exact event names & JSON keys** (include one short real or source-verified sample line when available) for:
  - Session header / `session_id` / `conversation_id` / cwd
  - User prompt
  - Model thinking / reasoning block
  - Tool call invocation (tool name + raw parameters/arguments)
  - Tool result (stdout, stderr, exit code, duration, file diff / patch)
  - Subagent / background task spawn & completion
  - Turn completion / final response / status / error
  - Token & cost accounting (`input_tokens`, `output_tokens`, `thinking_tokens` / `reasoning_tokens`, `cache_read_tokens`, `cache_write_tokens`, `total_tokens`, `cost_usd`)
  - **Lineage & usage aggregation provenance** (`parent_session_id`, `subagent_id`, `git_revision_field`, and whether reported usage/cost is `per_turn_exclusive`, `cumulative_with_children`, `both`, or `unknown` — so nested subagent costs are never double-counted)
- **Truncations / redactions:** Does the on-disk log truncate long tool outputs (and at what byte limit) or omit reasoning text by default? How do you disable truncation?

#### 4. Structured Stdio Streaming & Local Daemon Modes (Simultaneous TUI + Event Tap)
- **Bidirectional / headless stdio streaming:** Exact non-interactive flags (e.g., `agy -p --input-format stream-json --output-format stream-json`, `claude -p --input-format stream-json --output-format stream-json --include-partial-messages --verbose`, `codex exec --json`), exact protocol (`ndjson` vs `jsonrpc`), and whether `--json-schema` is supported.
- **Local daemon / app-server mode:** Commands such as `codex app-server`, `agy server`, `opencode serve`, `goose serve`/`web`, `harn serve`, protocol/endpoints, and **whether a human interactive TUI and a programmatic Backmux event tap can attach to the same running session simultaneously**.

#### 5. Essential Native Distribution, Auth & Monty Orchestration Fields
- **Native CLI vs. ACP bridge:** Exact native binary name and interactive TUI argv (without `--acp`/`acp`).
- **Ephemeral zero-install runner & persistent install:** Exact `npx --yes`, `uvx`, or per-target (`linux-x86_64`, `linux-aarch64`, `darwin-arm64`) binary archive URL + install command.
- **Auth & OAuth localhost callback relay:** Native login argv, API key env var names, credential file paths, browser launch mechanism (`$BROWSER`, `xdg-open`, `open`, `wslview`, `cmd.exe`), and OAuth `redirect_uri` localhost port pattern (`ephemeral` vs `fixed` + callback path).
- **Session/model/permission/MCP flags for Monty:** `--resume` / `--continue` / `--fork`, `--model` + `models` discovery + multi-model roles (e.g. planner/executor) + `--effort`, skip-permission/sandbox flags (plus conflicting flags), and `--mcp-config` CLI flag / config file path & format (`json` vs `toml`).
- **Official SDKs:** Exact PyPI / npm / crates.io package names (e.g., `@anthropic-ai/claude-agent-sdk`, `@openai/codex-sdk`, `@opencode-ai/sdk`).

---

### Required Deliverable Format

1. **47-Row Master Keystroke & Full-Log Matrix** with columns:
   `# | ID | Native Bin | Detail Toggle Key (raw hex) | Toggle Screen Mode | Live On-Disk Log Path | Format | Flushed Live? | Full-Log Unlock Flag/Env | Stdio Stream Mode | Daemon + Simultaneous TUI | Chatbox Min Rows | Auth / OAuth Port`
2. **47 Per-Harness Verified Spec Cards** (1 through 47) quoting exact flags, keybindings, file paths, SQLite DDL / JSONL sample lines, and source file citations (GitHub path or package file where the keybinding and log writer live).
3. **47 Machine-Readable JSON Objects** (valid JSON array) matching Backmux's `HarnessIntelligenceRecord` schema below:

```json
{
  "schema_version": 1,
  "identity": { "id": "", "registry_id": "", "display_name": "", "compact_name": "", "aliases": [], "homepage_url": "" },
  "svg_watermark": { "icon_url": "", "local_asset": null, "pattern_variant": "default", "monochrome_invert": false, "contrast_notes": "" },
  "distribution": {
    "native_bin": "",
    "interactive_argv": [],
    "strip_acp_flags": [],
    "ephemeral_runner": {
      "linux-x86_64": { "kind": "", "argv": [] },
      "linux-aarch64": { "kind": "", "argv": [] },
      "darwin-arm64": { "kind": "", "argv": [] }
    },
    "install_cmd": { "preferred": "", "alternatives": [] },
    "remote_attach_argv": []
  },
  "auth": {
    "login_argv": [],
    "env_keys": [],
    "secret_mappings": [],
    "credential_paths": [],
    "browser_interop": { "respects_browser_env": false, "launch_mechanism": "", "suppressed_by_ssh_or_no_display": false },
    "oauth_callback_relay": { "uses_localhost_callback": false, "port_mode": "none", "fixed_ports": [], "callback_paths": [], "device_code_flag": null }
  },
  "tui_gestures": {
    "detail_toggle_key": null,
    "detail_toggle_bytes_hex": null,
    "passthrough_chord": null,
    "alternate_toggles": [],
    "toggle_screen_behavior": "unknown",
    "chatbox_min_rows": null,
    "uses_mode_2026_sync": false
  },
  "full_log_extraction": {
    "sidecar_log_globs": { "linux": [], "macos": [], "wsl": [] },
    "format": "none",
    "sqlite_tables": [],
    "live_flushed_per_step": false,
    "unlock_flags": [],
    "unlock_env_vars": [],
    "otel_support": false,
    "event_schema": {
      "user_prompt": "", "thinking": "", "tool_call": "", "tool_result": "", "diff": "", "subagent": "", "turn_done": "",
      "usage_fields": { "input_tokens": "", "output_tokens": "", "thinking_tokens": "", "cache_read_tokens": "", "cache_write_tokens": "", "cost_usd": "" },
      "lineage_and_usage_provenance": { "parent_session_id": "", "subagent_id": "", "git_revision_field": "", "usage_aggregation": "unknown" }
    }
  },
  "structured_stdio_and_daemon": {
    "stdio_stream": { "supported": false, "argv": [], "protocol": "none", "multi_turn_stdin": false, "json_schema_flag": null, "partial_deltas_flag": null },
    "daemon_mode": { "supported": false, "argv": [], "protocol": "none", "simultaneous_tui_and_tap": false }
  },
  "control_and_monty_sdk": {
    "session": { "resume_argv": [], "continue_argv": [], "fork_argv": [], "session_id_path": "" },
    "models": { "model_flag": null, "list_models_argv": [], "effort_flag": null, "multi_model_roles": [] },
    "permissions": { "skip_permissions_argv": [], "conflict_flags": [], "sandbox_flags": [] },
    "mcp_injection": { "cli_flag": null, "config_path": "", "format": "none" },
    "official_sdks": { "pypi": null, "npm": null, "crates": null },
    "monty_capabilities": []
  }
}
```
