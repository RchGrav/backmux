# Honor Rating verification (#225)

Implemented on `feature/persona-honor-rating`, based on Stage 1 `ba58a5c6`.
Independent review and installation remain pending. No push or installation was
performed; protected build/policy files and the libth pin remain unchanged.

## Behavior and boundaries

Formal Todo reviews persist canonical evidence before ledger reconciliation.
Passing credit is unique per canonical ticket/persona root across reopened
attempts; failed rounds retain their attempt/revision identity. Accepted completion and session-qualified experience are distinct.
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

## Initial implementation verification (`e00a1216`)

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

## Gate 1 follow-up to `e00a1216`

The isolated native API regression `tests/test_honor_review_edges.py` reproduced
both blockers on the parent: reopened score-4 work had 20 coins and two evaluated
tickets; an invalidated score-4 pass still allowed Done. It also reproduced stale
acceptance after a different submission received a failed review.

Credit now uses one positive sample per canonical ticket/persona root across
operator reopen, and the denominator counts distinct canonical ticket IDs.
Immutable review candidates still describe each attempt and revision, allowing
fresh repair acceptance without another coin award. Failed rounds retain their
attempt/revision identity. Supervisor Whammy filtering remains in effect.

Done requires a surviving pass for the current reviewed delivery. Local bound
workspaces also require matching HEAD; explicit old revisions cannot override it.
Imported pending or rejected evidence cannot authorize acceptance. A new reviewed
repair can pass even when its positive coin credit was already consumed.

Existing ledger projections are repaired once, retaining immutable evidence and
recording corrected credit UIDs. The Todo schema upgrade visits only its own
positive legacy credits in batches of 128 and probes those correction IDs; it
removes obsolete derived coin/telemetry rows. Normal opens do not repeat this
history repair. The Todo schema-version assertion changes from 4 to 5 for these
indexes and migration; earlier behavioral assertions remain enabled.

The delivery lookup regression measures exactly 100 SQLite VM steps at both 100
and 10,000 unrelated historical review rows, with zero full scans and sorts.
SQLite originally selected the legacy score index and sorted; the query now
requires the matching ordered partial pass/failure index. Score is updated from
the latest formal review independently of coin credit, including repaired work.

Follow-up verification passed: `make lint` in 0.61 seconds, `git diff --check`,
strict workspace Clippy, `cargo test --locked --workspace` (1,017 passing tests,
five pre-existing ignored; 621 Backmux + 146 app + 43 libth unit tests plus
integration suites), and `make -j16 backmux backmux-test`. The new native API
regressions pass reopen, invalidation/repair, and stale revision cases. Existing
native Honor/80x24 help and scoped two-attempt interactive Todo tests also pass.
The existing explicit-bundle supervisor-approval test remains unchanged and passes;
unbound bundles are not incorrectly forced to match the enclosing project's HEAD.

Logs: `/tmp/honor-edge-{before,after}.log`, `/tmp/honor-rework-{clippy,workspace,
build,native,interactive}.log`. Fresh terminal captures:
`/tmp/backmux-honor-rework-e2e/`.

## Causal revocation follow-up to `68db9ac1`

The repeated-failure native case reproduced a remaining ordering bug: score 4,
noncausal score 2, then causal score 1 targeting that pass still allowed Done.
The earlier failed observation was the coin winner and incorrectly hid the later
revocation. Causal revocations now remain independent of coin canonicalization;
lookup is indexed by the referenced review UID with exact delivery and authority
checks. A failed observation earns only its original deduplicated penalty, while
any authenticated causal revocation can block acceptance and record an escaped
defect. A new reviewed repair can be accepted without another positive award.

The previous `a_superseded_failed_candidate_cannot_invalidate_the_canonical_pass`
Done-success assertion encoded the defect. The user explicitly requires its
replacement: later authenticated causal revocation denies Done; a repaired
revision with score 3 permits Done and preserves coins 8 and one evaluated ticket.
Unsigned/pending/rejected peer facts remain unable to revoke a trusted pass.

The existing escaped-defect test also changes its final expectation from zero
to one: an earlier positive coin/artifact winner cannot erase the exact causal
fact against a different formal review UID. Its supervisor fixture now identifies
the bound supervisor as the invalidating reviewer, matching production authority
validation. Other assertions remain in place; new tests cover both referenced
UIDs, all six arrival orders, signed import, consolidation, and migration.

Todo and ledger also share the same canonical supervisor-authority validator.
Malformed delivered legacy supervisor rows remain audit evidence but cannot
revoke acceptance; valid consolidated supervisor aliases and pending local
reviews retain their authority. Queries decode only exact scoped causal matches
and stop at the first valid revocation. The Todo 5→6 index upgrade does not rerun
the prior credit-history repair; the ledger backfills causal facts once.

Instrumentation holds the requested delivery constant: latest/pass/revocation
probes take 37/39/28 SQLite VM steps at both 100 and 10,000 unrelated history rows
(104 total), with zero full scans or sorts. With a real causal match and 100 versus
10,000 noncausal failures on that same ticket, the revocation probe takes exactly
42 steps in both fixtures. A separate ledger test confirms bounded indexed
reference work as unrelated causal facts grow from 100 to 10,000.

Final verification passed: 57 focused Honor tests; strict workspace Clippy;
`cargo test --locked --workspace` with 1,031 passing tests and five existing
ignored (635 Backmux, 146 app, 43 libth unit tests plus integration suites);
`make -j16 backmux backmux-test`; and all four native review-edge cases
(reopen, direct invalidation, stale revision, repeated failure). Native Honor
CLI/API, retained executions, free naming/returns, verified experience, 80×24
help, and scoped two-attempt interactive Todo checks also pass. `make lint`
completed in 0.56 seconds; `git diff --check` passes. Protected files and libth
remain unchanged. No push or installation was performed.

Logs: `/tmp/honor-causal-{before,after,focused,clippy,workspace,build,native,
interactive,lint}.log`. Terminal captures: `/tmp/backmux-honor-causal-e2e/`.
The parent binary fails only the new repeated-failure native case; the new
binary passes all four cases.
