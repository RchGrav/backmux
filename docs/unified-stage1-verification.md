# Unified Stage 1 verification

Integration branch: `feature/next-unified-stage`, based on `d10feedd`.
The five gated tracks were merged in the requested order:

| Track tip | Integration merge |
| --- | --- |
| P1–P5 `152925694b6f72066013efd710aebacd556407c6` | `aea71b8c` |
| A1–A3 `63a1f903218ba6fb0ae9de97badf92aecdf64695` | `8dbcd1e9` |
| A4/A5 `249dea2f9cc6d6151f91039bf33023c65f38064b` | `3d9c0483` |
| M1/M2 `c8767b1091ab3063eea591ed8ca223de6ffe8908` | `938ff412` |
| Blood BT1–BT3 `a535ffb9f419c0fbf84f2ef9bf71ce4965ece21b` | `fb1da3ce` |

The independently initialized libth checkout and gitlink both remain at
`8497179cc571aba6b3b7d9cf20d1e46dc227a36b`. The held R1–R4 tip `261bc6e8`
is not an ancestor. Stage 2 E4/E6 and T2/T3 were not merged. No push or install
was performed. Protected project instruction, design, build and CI files are
unchanged from the base.

## Reconciliation

- Retain Guided/Advanced listener drafts and Apply/Discard, with A4 access ports,
  manual PEM paths, the access guide and asynchronous Windows sharing previews.
- Retain the MCP tab, asynchronous service/tunnel status and private-tunnel
  guidance. Immediate MCP configuration saves touch only MCP settings, leaving
  unrelated listener drafts pending.
- Preserve all incoming test assertions. Tests using the old panel API now use
  `draft`, `visible_rows` and the first tab's `Guided` name; access configuration
  tests explicitly apply the listener draft before checking saved configuration.
- Split field definitions, status snapshot composition and configuration tests
  into dedicated modules to keep every source file within 600 lines.
- Keep the current fast-gate missing-`tests/fx_test.c` caveat and historical
  performance measurements separate in SPEC-STATUS. Preserve remote supervision,
  real ChatGPT workspace, public HTTPS and Windows acceptance limitations.

Four new Rust regressions cover shared access-field Apply semantics, MCP saves
that preserve listener drafts, the MCP tab after LAN selection, and Guided
Internet access fields. The native Server-panel test also checks the MCP tab and
its guidance alongside both access-guide checks.

## macOS checks

- `make lint`: passed in 0.59 seconds; layer dependencies, file sizes and
  architecture/specification invariants clean. `git diff --check` against
  `d10feedd` passed.

- Strict locked workspace Clippy: passed with `-D warnings`.
- Locked workspace library tests: 549 Backmux, 133 backmux-app and 43 libth
  passed; existing ignores remain 4, 0 and 1 respectively.
- Full locked package tests: Backmux and backmux-app passed, including binary
  and documentation targets where present.
- `make -j16 backmux backmux-test`: passed. The linker reports existing bundled
  object deployment-target warnings (macOS 26.2 objects versus target 26.0).
- `test_agy_messages.py`, `test_scroll_cache.sh`, `test_msg_sender_siblings.py`,
  `test_todo_interactive.py` and `test_web_listeners.py`: passed.
- `test_web_panel.sh`: passed at 64×18, 80×24 and 120×40 through Backmux's own
  terminal-control path, including the merged Access guide and MCP tab.
- `test_access_a1_a3.py`: passed local listener diagnostics, TLS trust, pairing,
  discovery, relay lifecycle, revocation and secret-persistence assertions.

Two unchanged tests failed intermittently during verification and passed in
other full runs: `observer_reads_and_seeks_produce_identical_pinot_archive`
compared differing timing bytes from independently scheduled recordings, and
`real_tls_invite_tofu_mux_caps_and_oauth_callback_relay` reported `peer link
closed` at its first ping. Their assertions and implementation were not changed.
These remain reproducibility caveats, not evidence of consistently clean runs.

Linux-only hidden-fd coverage is inherited from the supervisor's completed #221
Gate 1 report, not rerun on macOS. `test_web_access.py` uses Linux inotify, and
PowerShell is unavailable for `test_windows_share.py`; the supported macOS
listener and access fixtures above were run instead. No fresh Blood compiler or
cross-language differential run is claimed. Blood remains standalone.
