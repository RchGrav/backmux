# Honor Rating verification (#225)

Implemented on `feature/persona-honor-rating`, based on Stage 1 `ba58a5c6`.
Independent review and installation remain pending. No push or installation was
performed; protected build/policy files and the libth pin remain unchanged.

## Behavior and boundaries

Formal Todo reviews persist canonical evidence before ledger reconciliation.
Passing credit is unique per ticket/root/epoch; failed rounds are unique per
revision. Accepted completion and session-qualified experience are distinct.
Signed peer evidence, scoped review authority, transitive historical identity
checks, and deterministic consolidation/Whammy replay prevent duplicate credit
and unauthorized imported reviews. Pending or rejected imported evidence is
visible in Todo inspection. Legacy spendable balances remain inert audit data.

Free rename and fresh persona names enforce `^[a-z]{1,7}_[a-z]{1,7}$`, while old
names still resolve. Returns preserve persona identity and retained process
records; automatic process aliases are allocated separately for each execution.
The operator-only upper-tier controls and worker Rating lottery share the
non-spendable accounting model. Help shows bounded identity, stats, optional
accomplishment, and project notes before the active Todo card.

## Verification evidence

- `make lint`: passed in 0.58 seconds; file limits, layer direction, invariants.
- `git diff --check`: passed.
- `cargo clippy --locked --workspace --all-targets -- -D warnings`: passed.
- `cargo test --locked --workspace`: 1,001 tests passed, five existing ignored;
  includes 605 Backmux, 146 app, and 43 libth unit tests plus integration suites.
- `cargo test --locked -p backmux -p backmux-app`: repeated after final helper
  naming/error-text cleanup.
- `make -j16 backmux backmux-test`: both native binaries built.
- `tests/test_honor_rating.py`: native CLI/API review, self-credit rejection,
  Done fencing, free rename/returns, zero-work experience protection, three
  retained executions, and real 80x24 standalone/Todo/rated help passed.
- `tests/test_todo_interactive.py`: two scoped attempts in one persistent process,
  isolated local worktrees, separate measured usage, and preservation on stop.
- `tests/test_backmux.sh` with `BACKMUX_TEST_ONLY=test_help_`: all three help
  integration tests passed, including full source equality and command discovery.
- Help lookup at 100 versus 10,000 unrelated rows: 243 SQLite VM steps, zero
  full-scan steps, nine statements; page-cache misses 18 versus 22. No blocking
  ledger lock, absent-store creation, or Git root-history walk.

Native screenshots and text captures: `/tmp/backmux-honor-rating-e2e/`.
Local command logs: `/tmp/honor-{clippy-final,tests-final,packages-final,
build-final,native-e2e,todo-interactive,help-e2e}.log`.

## Explicit assertion migration and caveats

Every replaced #133/#160 assertion is inventoried in
[the core migration report](honor-test-migration.md), with linked lifecycle,
surface, sync, and Todo inventories. Removed spending, arbitrary award, bounty,
heat, and perk assertions are replaced by rejection or verified-review tests;
identity, isolation, provenance, and statistical-sampling assertions remain.

C changes only maintain the existing help adapter: `agents --help` opens the
command reference (`help personas`), while `help agents` keeps the task index.
Long pre-existing MCP/Web reference lines are reflowed without dropping text.

Raw `backmux run -dt codex` still bypasses the existing persona reservation
path; the verified native path is profile/API `process.launch`. Old signing
keys must remain enrolled for previously unseen historical signed peer events;
otherwise import fails closed without advancing its cursor. These limits are
also recorded in SPEC-STATUS. Native linking emits the existing macOS deployment
version warnings for bundled zstd objects; strict Rust Clippy has no warnings.
