# Backmux Harness Intelligence & Enhanced 47-Harness JSON Specification

**Status:** Authoritative design specification for native harness discovery, `Ctrl-O` full-log interception, Zstd trajectory indexing, and Monty Python orchestration across all 47 AI coding agent CLI harnesses.  
**Related specs:** [general-spec.md](general-spec.md) · [pinotcord-spec.md](pinotcord-spec.md) (v3.0 unified visual + `.traj.zst` durable trajectory model) · [harness-deep-research-prompt.md](harness-deep-research-prompt.md).

---

## 1. Core Architecture: Registry Feed vs. Native Execution

Backmux ingests `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json` (plus `aider` = 47 harnesses total) **strictly as a discovery, package/distribution, and SVG icon seed**—never as a hardcoded tiny built-in list and never forcing interactive sessions through limited ACP wrappers.

For each harness, Backmux maintains an enhanced JSON capability record (`HarnessIntelligenceRecord`) layered on top of the ingested registry entry inside `~/.cache/backmux/agent-registry.json` (and versioned overlay data). That record lets Backmux:

1. Run harnesses directly in their full native TUI (with zero-install ephemeral runners or persistent installs) and native auth flows.
2. Render each harness's custom SVG-derived console background watermark pattern.
3. Tap each harness's **full structured logs** continuously into append-only Zstd (`.traj.zst`).
4. **Intercept TUI verbose/trajectory toggle keystrokes (e.g. `Ctrl-O`)** and route straight into Backmux's filtered, searchable full-log viewer instead of flooding the PTY with megabytes of raw ANSI.
5. Expose each harness's real native CLI/stdio/daemon surface uniformly to **Monty** (built-in Python scripting).

---

## 2. Harness-Intelligent `Ctrl-O` Interception & Augmented Full-Log Viewer

Many interactive coding harnesses bind a keystroke (such as `Ctrl-O` / `0x0F` in `agy` and `claude`) that expands collapsed tool calls, thinking traces, and command output by issuing `CSI 2 J + CSI 3 J` (`ED 2 + ED 3`) and dumping megabytes of raw ANSI onto the PTY.

When a pane runs a recognized harness whose `HarnessIntelligenceRecord` declares `tui_gestures.detail_toggle_key`:

1. **Intercept instead of flooding:** In both the native TUI compositor and the web player, pressing `detail_toggle_key` (e.g. `Ctrl-O`) is intercepted before reaching the PTY.
2. **Pass-through escape hatch:** `Prefix + <detail_toggle_key>` (e.g. `Ctrl-Space` then `Ctrl-O`) explicitly forwards the raw byte (e.g. `0x0F`) to the PTY when the user actually wants the harness's own expanded TUI screen.
3. **Direct jump into compressed full log + Backmux filtering:** Intercepting opens Backmux's **Augmented Trajectory Viewer** directly over:
   - The **continuous-window `.traj.zst` full log** (fed from live sidecar `.jsonl`/SQLite tailing via `inotify`/`kqueue`, or bidirectional stdio `stream-json` / `app-server` events for headless/daemon runs), OR
   - **Clean-log extraction from `.pinot`** as the automatic fallback when a harness provides no structured sidecar or stdio log.
4. **Built-in filtering & search augmentation:** The viewer applies Backmux's FNV-32 spinner-deduplicated, ANSI- and case-stripped search together with structured facet filters:
   - **Facets:** `all`, `prompt`, `thinking`, `tool_call`, `tool_result`, `diff`, `error`, `subagent`, `usage`.
   - **Cross-linking:** Clicking any event jumps `.pinot` playback to the matching beat/timestamp (`Esc` or `Ctrl-O` returns instantly to the untouched live terminal).
   - **Zero-copy replication:** `.traj.zst` replicates incrementally once by byte watermark—never reversed or re-transmitted on resize.

---

## 3. Enhanced `HarnessIntelligenceRecord` JSON Schema

Every one of the 47 harnesses carries a record conforming to the schema below. Fields not verifiable from public source/docs/binaries must be explicitly marked `"unknown"` and verified empirically rather than guessed.

```json
{
  "schema_version": 1,
  "identity": {
    "id": "agy",
    "registry_id": "antigravity-acp",
    "display_name": "Google Antigravity",
    "compact_name": "Antigravity",
    "aliases": ["antigravity", "antigravity-acp"],
    "homepage_url": "https://antigravity.google"
  },
  "svg_watermark": {
    "icon_url": "https://cdn.agentclientprotocol.com/registry/v1/latest/icons/antigravity.svg",
    "local_asset": null,
    "pattern_variant": "default",
    "monochrome_invert": false,
    "contrast_notes": ""
  },
  "distribution": {
    "native_bin": "agy",
    "interactive_argv": ["agy"],
    "strip_acp_flags": ["--acp", "acp"],
    "ephemeral_runner": {
      "linux-x86_64": { "kind": "npx|uvx|archive|none", "argv": [] },
      "linux-aarch64": { "kind": "npx|uvx|archive|none", "argv": [] },
      "darwin-arm64": { "kind": "npx|uvx|archive|none", "argv": [] }
    },
    "install_cmd": { "preferred": "", "alternatives": [] },
    "remote_attach_argv": ["--server"]
  },
  "auth": {
    "login_argv": ["login"],
    "env_keys": ["GEMINI_API_KEY"],
    "secret_mappings": [{ "env": "GEMINI_API_KEY", "vault_key": "gemini-api-key" }],
    "credential_paths": ["~/.config/..."],
    "browser_interop": {
      "respects_browser_env": true,
      "launch_mechanism": "$BROWSER | xdg-open | open | wslview | cmd.exe",
      "suppressed_by_ssh_or_no_display": false
    },
    "oauth_callback_relay": {
      "uses_localhost_callback": true,
      "port_mode": "ephemeral|fixed|none",
      "fixed_ports": [],
      "callback_paths": ["/callback"],
      "device_code_flag": null
    }
  },
  "tui_gestures": {
    "detail_toggle_key": "C-o",
    "detail_toggle_bytes_hex": "0f",
    "passthrough_chord": "Prefix C-o",
    "alternate_toggles": [{ "key": "", "command": "", "scope": "thinking|tools|logs|debug" }],
    "toggle_screen_behavior": "primary_ed2_ed3|alt_1049h|inline_fold|pager",
    "chatbox_min_rows": 5,
    "uses_mode_2026_sync": true
  },
  "full_log_extraction": {
    "sidecar_log_globs": {
      "linux": [],
      "macos": [],
      "wsl": []
    },
    "format": "jsonl|ndjson|sqlite|markdown|otlp|none",
    "sqlite_tables": [],
    "live_flushed_per_step": true,
    "unlock_flags": ["--log-file", "--verbose"],
    "unlock_env_vars": [],
    "otel_support": false,
    "event_schema": {
      "user_prompt": "",
      "thinking": "",
      "tool_call": "",
      "tool_result": "",
      "diff": "",
      "subagent": "",
      "turn_done": "",
      "usage_fields": {
        "input_tokens": "",
        "output_tokens": "",
        "thinking_tokens": "",
        "cache_read_tokens": "",
        "cache_write_tokens": "",
        "cost_usd": ""
      },
      "lineage_and_usage_provenance": {
        "parent_session_id": "",
        "subagent_id": "",
        "git_revision_field": "",
        "usage_aggregation": "per_turn_exclusive|cumulative_with_children|both|unknown"
      }
    }
  },
  "structured_stdio_and_daemon": {
    "stdio_stream": {
      "supported": true,
      "argv": ["-p", "--input-format", "stream-json", "--output-format", "stream-json"],
      "protocol": "ndjson|jsonrpc_app_server|http_sse|none",
      "multi_turn_stdin": true,
      "json_schema_flag": "--json-schema",
      "partial_deltas_flag": null
    },
    "daemon_mode": {
      "supported": true,
      "argv": ["server"],
      "protocol": "http|ws|unix_rpc|none",
      "simultaneous_tui_and_tap": true
    }
  },
  "control_and_monty_sdk": {
    "session": {
      "resume_argv": ["--resume"],
      "continue_argv": ["--continue"],
      "fork_argv": [],
      "session_id_path": "$.conversation_id"
    },
    "models": {
      "model_flag": "--model",
      "list_models_argv": ["models"],
      "effort_flag": "--effort",
      "multi_model_roles": ["planner", "executor"]
    },
    "permissions": {
      "skip_permissions_argv": ["--dangerously-skip-permissions"],
      "conflict_flags": ["--dangerously-skip-permissions"],
      "sandbox_flags": ["--sandbox"]
    },
    "mcp_injection": {
      "cli_flag": null,
      "config_path": "",
      "format": "json|toml|none"
    },
    "official_sdks": { "pypi": null, "npm": null, "crates": null },
    "monty_capabilities": [
      "turn",
      "stream_events",
      "set_model",
      "set_effort",
      "resume",
      "usage"
    ]
  }
}
```

---

## 4. Field Semantics, Evidence Standard & Validation Rules

- **Evidence standard (`~/brain/acp research.md` & `deep_research_prompt.md`):** Tag material claims across populated harness records and research cards as **`[Verified]`** (traced to primary source URL/repo file + date), **`[Inferred]`** (derived design/risk analysis), **`[Unverified]`**, or **`[Unverified — source unavailable]`**. Never fabricate flags, ports, or schemas.
- **Lineage & usage provenance:** `full_log_extraction.event_schema.lineage_and_usage_provenance` explicitly distinguishes `per_turn_exclusive` from `cumulative_with_children` cost/token reporting (per `~/brain/acp research.md` Finding #5) so Backmux never double-counts nested subagent spend, and links process records <-> `.pinot` beats <-> `.traj.zst` events <-> git revisions.
- **No hardcoded ACP assumption:** `identity.registry_id` links back to the ACP registry entry for updates and icons, while `distribution.interactive_argv`, `structured_stdio_and_daemon`, and `full_log_extraction` always target the harness's full native capabilities.
- **Deterministic key interception:** Backmux intercepts `tui_gestures.detail_toggle_key` only when the pane's detected foreground harness matches `identity.id` / `identity.aliases` / `distribution.native_bin` and the pane is not already inside Backmux's trajectory viewer or copy/scrollback overlay.
- **Safe remote OAuth relay:** When launching `auth.login_argv` on a remote host, Backmux intercepts `$BROWSER <url>` via interop (WSL `wslview`/`cmd.exe /c start`, macOS `open`, Linux `xdg-open`), inspects `redirect_uri` against `oauth_callback_relay`, and opens a scoped reverse tunnel for the ephemeral or fixed localhost port so the OAuth callback returns cleanly to the remote harness.
- **Live watch-before-check tailing:** When `full_log_extraction.sidecar_log_globs` matches a session file, Backmux registers an `inotify` / `EVFILT_VNODE` watch on its parent directory *before* reading the initial tail, feeding new lines straight into `.traj.zst` with zero polling timers.
- **Monty orchestration contract:** `control_and_monty_sdk.monty_capabilities` declares which normalized Python methods (`turn()`, `stream_events()`, `set_model()`, `set_effort()`, `resume()`, `fork()`, `inject_mcp()`, `usage()`) are available for that harness without hiding native options such as multi-model planner/executor roles.
