# Agent performance verification: #186, #203, #204, #205

Verified in `feature/next-agents-p1-p3` on 2026-12-29 by `amber_sentinel`.
Specification: `origin/feature/progressive-search-spec:docs/proposals/backmux-next/AGENT-PERFORMANCE.md`, sections P1–P3, plus the ticket directives and Comment 1152.

## Implemented and covered

- Supervisor bindings resolve canonical process/persona IDs and verified legacy display names, including `square_earth` / `d33946cab78e`. Independent-review and anti-self-award restrictions remain enforced. Keyed award retries are idempotent; changed payloads are rejected.
- Explicit persona restoration accepts `--persona <id_or_name>` alongside the existing weighted lottery. Local launches reject invalid or occupied explicit choices before publishing. Bound supervisors use ticket context; unrelated workers cannot choose another persona.
- Economy reports expose issuance, circulating balances, spending/sinks, transfers, current reward prices and project bounty opportunities. Historical awards and prices are unchanged; no exchange rates are established.
- Attempts retain persona identity, actual provider/model/version/effort intervals, role, task family, complexity, timing, review and rework outcomes. Configured model targets are not reported as observed models.
- Cumulative token ingestion handles baselines, resets, partial counters, duplicate/out-of-order samples and shared quota windows. Rolling rates use a common wall-time window; context, tokens and provider capacity remain separate units.
- Routing honors explicit selections and configured providers, escalates task demands, and shifts eligible work to Codex when another provider is exhausted or projected to exhaust its quota. Native launch arguments carry selected model and effort.
- MCP dispatch, Todo detail rendering and growing tests were separated by responsibility. All changed/new files are at most 600 lines. No test assertions were removed. The event-preservation test now expects schema version 2 because new telemetry tables require that migration.

## Validation

| Check | Result |
| --- | --- |
| `make lint` | Passed; 0.553 seconds; dependency direction, line limits and architecture invariants clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | Passed; zero warnings |
| `cargo test -p backmux --lib -- --test-threads=1` | 444 passed, zero failed, 3 ignored; 31.06 seconds; includes persona API, Todo, telemetry, routing and MCP |
| `make -j8 CARGO_PROFILE=dev-fast backmux backmux-test` | Passed for both binaries |
| `git diff --check` | Passed |
| Native terminal verification | Isolated Backmux sessions at 80×24 and 120×40; unknown and populated usage, provider quota and context rendering; changed Todo help checked separately |

Full command output, ledger fingerprints and terminal captures are retained in the local validation evidence directory linked from each ticket's Supervisor Review handoff. Rust test output is also posted in full as ticket comments.

The binaries link with existing deployment-target warnings: dependency objects built for macOS 26.2 are linked with target 26.0. This does not affect the zero-warning Clippy result.

## Historical ledger preservation

Read-only before/after queries (`ORDER BY 1`) produced identical SHA-256 fingerprints for all rows in `personas`, `persona_events`, `persona_accomplishments` and `persona_active_leases`. The installation retains 8 personas, 445 coins, 21 events, 13 accomplishments, zero active leases and zero reincarnations. There are zero duplicate event transaction IDs. No historical award was retried or reminted.

The Comment 1152 audit still does not prove live consumption collection: the production journal has zero `todo_runs`, `todo_usage` and `todo_quota` rows, 83 telemetry rows (75 at the initial audit) and seven legacy supervisor-name bindings. Isolated synthetic observations used in tests and terminal captures are not installation spend evidence.

## Remaining limitations and unrelated checks

- Isolated `todo init` rejected a clean-environment local shell as unauthorized; ticket creation worked. Terminal control accepted `C-g` rather than `Ctrl-g`; captures and teardown completed through Backmux.
- The full help-source regression stops at the existing `agents` topic collision (#171). Assertions remain intact.
- `make -n test-fast` confirms the existing missing `tests/fx_test.c` prerequisite in the protected Makefile. The fast aggregate target cannot finish until that separate build defect is repaired. The requested Rust suites were run directly.
- Native providers require reported usage (ACP events, completion files or external observations); missing reports are unknown, not zero spend. No paid provider workload or production award chain was run.
- Remote native SSH launches still bypass persona reservation on both the local wrapper and remote harness. Local explicit restoration is verified; remote continuity is not established.
- No installation, push, release, primary-checkout edit or submodule change was performed. Running user sessions retain their existing executable.
